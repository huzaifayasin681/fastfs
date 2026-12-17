export interface FileEntry {
  path: string;
  name: string;
  is_dir: boolean;
  is_symlink: boolean;
  size_bytes: number;
  modified_unix_secs: number | null;
  is_hidden: boolean;
}

export interface MountedDrive {
  name: string;
  path: string;
  fs_type: string;
}

export interface SystemLocations {
  home: string | null;
  desktop: string | null;
  documents: string | null;
  downloads: string | null;
  root: string;
  drives: MountedDrive[];
}

export interface DirectoryListing {
  path: string;
  entries: FileEntry[];
  elapsed_ms: number;
}

export interface FolderSummary {
  path: string;
  total_files: number;
  total_dirs: number;
  total_bytes: number;
  elapsed_ms: number;
  errors_skipped: number;
}

export interface EngineInfo {
  version: string;
  target_os: string;
  cpu_cores: number;
  copy_file_range_available: boolean;
}

export interface TransferProgress {
  files_copied: number;
  files_skipped: number;
  total_files: number;
  bytes_copied: number;
  total_bytes: number;
  current_file: string;
  elapsed_ms: number;
}

export interface CopyReport {
  files_copied: number;
  files_skipped: number;
  dirs_created: number;
  bytes_copied: number;
  elapsed_ms: number;
  throughput_mb_s: number;
  files_per_sec: number;
  cancelled: boolean;
  errors: string[];
}

export interface LocalNetworkInfo {
  device_name: string;
  ip_addr: string;
  quic_port: number;
  save_dir: string;
}

export interface PeerInfo {
  device_id: string;
  device_name: string;
  ip_addr: string;
  port: number;
  os_type: string;
  protocol_version: string;
  last_seen_unix_secs: number;
}

export type PeerEvent =
  | { Found: PeerInfo }
  | { Removed: { device_id: string; device_name: string } };

export interface TransferOffer {
  transfer_id: string;
  sender_name: string;
  sender_os: string;
  item_names: string[];
  total_files: number;
  total_bytes: number;
  respect_gitignore: boolean;
}

export interface TransferSummary {
  transfer_id: string;
  files_transferred: number;
  bytes_transferred: number;
  compressed_bytes_wire: number;
  elapsed_ms: number;
  throughput_mb_s: number;
  files_per_sec: number;
  cancelled: boolean;
}

export interface SharedEntry {
  id: number;
  name: string;
  path: string;
  is_dir: boolean;
  size_bytes: number;
}

export type WebDropEvent =
  | { FileUploaded: { file_name: string; saved_path: string; bytes_written: number } }
  | { FileDownloaded: { item_name: string; bytes_sent: number } }
  | { TextReceived: { text: string } };

export interface WebDropInfo {
  url: string;
  qr_svg: string;
  port: number;
  token: string;
  pin: string | null;
  shared_items: SharedEntry[];
}

export interface DiskSpaceInfo {
  available_bytes: number;
  total_bytes: number;
}

export interface FilePreview {
  kind: "text" | "markdown" | "image" | "pdf" | "video" | "audio" | "binary" | string;
  content: string;
  size_bytes: number;
  truncated: boolean;
  width: number | null;
  height: number | null;
}

export type OutputImageFormat = "png" | "jpg" | "webp" | "bmp" | "ico" | "gif" | "tiff";

export interface ConvertReport {
  converted: number;
  failed: number;
  total_input_bytes: number;
  total_output_bytes: number;
  elapsed_ms: number;
  cancelled: boolean;
  output_paths: string[];
  errors: string[];
}

export interface BookmarkItem {
  name: string;
  path: string;
}

export interface UserConfig {
  bookmarks: BookmarkItem[];
  view_mode: "list" | "grid";
  include_hidden: boolean;
  sort_by: "name" | "size" | "modified" | "type";
  sort_asc: boolean;
}

export interface ArchiveReport {
  output_path: string;
  files_processed: number;
  total_bytes: number;
  elapsed_ms: number;
}

export interface UsageItem {
  name: string;
  path: string;
  is_dir: boolean;
  size_bytes: number;
  file_count: number;
  percent: number;
}

export interface LargeFileItem {
  name: string;
  path: string;
  size_bytes: number;
}

export interface DiskUsageReport {
  root: string;
  total_bytes: number;
  total_files: number;
  total_dirs: number;
  elapsed_ms: number;
  children: UsageItem[];
  largest_files: LargeFileItem[];
}

export interface DuplicateGroup {
  sha256: string;
  size_bytes: number;
  wasted_bytes: number;
  paths: string[];
}

export interface DuplicateReport {
  root: string;
  scanned_files: number;
  duplicate_groups: DuplicateGroup[];
  total_duplicate_files: number;
  total_wasted_bytes: number;
  elapsed_ms: number;
}

export interface GitRepoStatus {
  branch: string;
  repo_root: string;
  statuses: Record<string, string>;
}

export interface ContentMatch {
  path: string;
  file_name: string;
  line_number: number;
  line_text: string;
}

export interface ContentSearchResponse {
  query: string;
  matches: ContentMatch[];
  files_searched: number;
  elapsed_ms: number;
}

export interface AndroidDeviceInfo {
  serial: string;
  model: string;
  transport: string;
  battery_percent: number | null;
  is_charging: boolean;
  storage_free_bytes: number | null;
  storage_total_bytes: number | null;
  wifi_ip: string | null;
}

export interface AndroidFileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size_bytes: number;
}

export interface CameraSyncReport {
  synced_files: number;
  skipped_existing: number;
  destination_dir: string;
}

export interface PairingBundle {
  host_name: string;
  host_ip: string;
  ecosystem_port: number;
  quic_port: number;
  device_id: string;
  shared_secret_hex: string;
  pair_url: string;
  qr_svg: string;
}

export interface IndexStats {
  root: string;
  total_entries: number;
  build_ms: number;
}

export interface SearchResponse {
  query: string;
  matches: FileEntry[];
  total_indexed: number;
  elapsed_ms: number;
}

export type ConflictPolicy = "overwrite" | "skip" | "keep_both";
