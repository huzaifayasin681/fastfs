import type { FileEntry } from "./types";

export function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const idx = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const val = bytes / Math.pow(1024, idx);
  return idx === 0 ? `${bytes} B` : `${val.toFixed(val >= 100 ? 0 : val >= 10 ? 1 : 2)} ${units[idx]}`;
}

export function formatModified(unixSecs: number | null): string {
  if (unixSecs === null) return "—";
  const d = new Date(unixSecs * 1000);
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const min = String(d.getMinutes()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd} ${hh}:${min}`;
}

export function formatEntryType(entry: FileEntry): string {
  if (entry.is_symlink) return "Symlink";
  if (entry.is_dir) return "Folder";
  const dot = entry.name.lastIndexOf(".");
  if (dot > 0 && dot < entry.name.length - 1) {
    return entry.name.slice(dot + 1).toUpperCase();
  }
  return "File";
}

export function getParentPath(path: string): string | null {
  if (!path || path === "/") return null;
  const trimmed = path.endsWith("/") && path.length > 1 ? path.slice(0, -1) : path;
  const idx = trimmed.lastIndexOf("/");
  if (idx <= 0) return "/";
  return trimmed.slice(0, idx);
}

export interface BreadcrumbSegment {
  label: string;
  path: string;
}

export function buildBreadcrumbs(path: string): BreadcrumbSegment[] {
  if (!path || path === "/") {
    return [{ label: "/", path: "/" }];
  }
  const parts = path.split("/").filter(Boolean);
  const segments: BreadcrumbSegment[] = [{ label: "/", path: "/" }];
  let current = "";
  for (const part of parts) {
    current += `/${part}`;
    segments.push({ label: part, path: current });
  }
  return segments;
}
