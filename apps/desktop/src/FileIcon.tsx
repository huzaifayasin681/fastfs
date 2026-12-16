import {
  File,
  FileArchive,
  FileAudio,
  FileCode2,
  FileImage,
  FileSpreadsheet,
  FileText,
  FileVideo,
  Folder,
  Link2,
  Terminal,
} from "lucide-react";
import type { FileEntry } from "./types";

interface FileIconProps {
  entry: FileEntry;
  className?: string;
}

export function FileTypeIcon({ entry, className = "w-4 h-4 shrink-0" }: FileIconProps) {
  if (entry.is_symlink) {
    return <Link2 className={`${className} text-neutral-400`} />;
  }
  if (entry.is_dir) {
    return <Folder className={`${className} text-[#5b9bd5] fill-[#5b9bd5]/25`} />;
  }

  const dot = entry.name.lastIndexOf(".");
  const ext = dot > 0 ? entry.name.slice(dot + 1).toLowerCase() : "";

  switch (ext) {
    case "rs":
    case "ts":
    case "tsx":
    case "js":
    case "jsx":
    case "py":
    case "go":
    case "c":
    case "cpp":
    case "h":
    case "java":
    case "kt":
    case "dart":
    case "swift":
    case "html":
    case "css":
    case "scss":
    case "json":
    case "yaml":
    case "yml":
    case "toml":
    case "xml":
      return <FileCode2 className={`${className} text-neutral-400`} />;

    case "sh":
    case "bash":
    case "zsh":
      return <Terminal className={`${className} text-neutral-400`} />;

    case "png":
    case "jpg":
    case "jpeg":
    case "webp":
    case "gif":
    case "svg":
    case "ico":
      return <FileImage className={`${className} text-neutral-400`} />;

    case "mp4":
    case "mkv":
    case "mov":
    case "avi":
    case "webm":
      return <FileVideo className={`${className} text-neutral-400`} />;

    case "mp3":
    case "wav":
    case "flac":
    case "ogg":
      return <FileAudio className={`${className} text-neutral-400`} />;

    case "zip":
    case "tar":
    case "gz":
    case "zst":
    case "xz":
    case "7z":
    case "rar":
    case "deb":
      return <FileArchive className={`${className} text-neutral-400`} />;

    case "csv":
    case "xls":
    case "xlsx":
      return <FileSpreadsheet className={`${className} text-neutral-400`} />;

    case "md":
    case "txt":
    case "pdf":
    case "doc":
    case "docx":
    case "log":
      return <FileText className={`${className} text-neutral-400`} />;

    default:
      return <File className={`${className} text-neutral-500`} />;
  }
}
