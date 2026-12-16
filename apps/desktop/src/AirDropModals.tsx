import { useState } from "react";
import { Check, Copy, FolderOpen, Plus, QrCode, Radio, Send, Upload, X } from "lucide-react";
import type {
  PeerInfo,
  TransferOffer,
  TransferProgress,
  TransferSummary,
  WebDropInfo,
} from "./types";
import { formatBytes } from "./utils";

interface SendConfirmModalProps {
  peer: PeerInfo;
  itemCount: number;
  respectGitignore: boolean;
  onToggleGitignore: (val: boolean) => void;
  onConfirm: () => void;
  onClose: () => void;
}

export function SendAirDropModal({
  peer,
  itemCount,
  respectGitignore,
  onToggleGitignore,
  onConfirm,
  onClose,
}: SendConfirmModalProps) {
  return (
    <div
      className="fixed inset-0 z-50 bg-black/60 flex items-center justify-center"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-96 rounded-xl bg-[#18181b] border border-zinc-700 shadow-2xl p-4 space-y-3.5"
      >
        <div className="flex items-center gap-2 text-sm font-semibold text-neutral-100">
          <Send className="w-4 h-4 text-neutral-400" />
          <span>Send via AirDrop</span>
        </div>
        <p className="text-xs text-neutral-300 leading-relaxed">
          Send <span className="font-semibold text-neutral-100">{itemCount} selected item(s)</span>{" "}
          to <span className="font-semibold text-white">{peer.device_name}</span> ({peer.ip_addr}:
          {peer.port})?
        </p>
        <label className="flex items-center gap-2 text-xs text-neutral-300 cursor-pointer">
          <input
            type="checkbox"
            checked={respectGitignore}
            onChange={(e) => onToggleGitignore(e.target.checked)}
            className="rounded border-neutral-600 bg-neutral-900 accent-[#2563eb]"
          />
          <span>Respect .gitignore (skip build caches &amp; logs)</span>
        </label>
        <div className="flex justify-end gap-2 pt-1">
          <button
            type="button"
            onClick={onClose}
            className="h-8 px-3 rounded-md text-xs bg-[#2e2e2e] text-neutral-200 hover:bg-[#3a3a3a] cursor-pointer"
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={onConfirm}
            className="h-8 px-3 rounded-md text-xs font-medium bg-[#2563eb] text-white hover:bg-[#1d4ed8] cursor-pointer"
          >
            Send
          </button>
        </div>
      </div>
    </div>
  );
}

interface IncomingOfferModalProps {
  offer: TransferOffer;
  onRespond: (accept: boolean) => void;
}

export function IncomingAirDropModal({ offer, onRespond }: IncomingOfferModalProps) {
  return (
    <div className="fixed inset-0 z-50 bg-black/65 flex items-center justify-center">
      <div className="w-[420px] rounded-xl bg-[#18181b] border border-sky-500/40 shadow-2xl p-4 space-y-3.5">
        <div className="flex items-center gap-2">
          <div className="w-8 h-8 rounded-full bg-sky-500/15 border border-sky-500/30 flex items-center justify-center">
            <Radio className="w-4 h-4 text-sky-400" />
          </div>
          <div>
            <h2 className="text-sm font-semibold text-zinc-100">Incoming AirDrop Transfer</h2>
            <p className="text-[11px] text-zinc-400">Encrypted QUIC TLS 1.3</p>
          </div>
        </div>

        <p className="text-xs text-zinc-200 leading-relaxed">
          <span className="font-semibold text-sky-300">{offer.sender_name}</span> (
          <span className="uppercase font-mono text-[11px] text-zinc-400">{offer.sender_os}</span>)
          wants to send{" "}
          <span className="font-semibold text-zinc-100">
            {offer.total_files.toLocaleString()} item{offer.total_files === 1 ? "" : "s"}
          </span>{" "}
          (<span className="font-mono text-emerald-400">{formatBytes(offer.total_bytes)}</span>).
        </p>

        {offer.item_names.length > 0 && (
          <div className="max-h-28 overflow-y-auto rounded-md bg-[#09090b] border border-zinc-800 p-2 space-y-1">
            {offer.item_names.slice(0, 8).map((name, i) => (
              <div key={`${name}-${i}`} className="text-xs font-mono text-zinc-300 truncate">
                • {name}
              </div>
            ))}
            {offer.item_names.length > 8 && (
              <div className="text-[11px] text-zinc-500">
                +{offer.item_names.length - 8} more items
              </div>
            )}
          </div>
        )}

        <div className="flex justify-end gap-2 pt-1">
          <button
            type="button"
            onClick={() => onRespond(false)}
            className="h-8 px-3 rounded-md text-xs flex items-center gap-1.5 bg-zinc-800 text-zinc-300 hover:bg-rose-500/20 hover:text-rose-300 cursor-pointer"
          >
            <X className="w-3.5 h-3.5" />
            <span>Decline</span>
          </button>
          <button
            type="button"
            onClick={() => onRespond(true)}
            className="h-8 px-3.5 rounded-md text-xs font-medium flex items-center gap-1.5 bg-emerald-600 text-white hover:bg-emerald-500 cursor-pointer"
          >
            <Check className="w-3.5 h-3.5" />
            <span>Accept</span>
          </button>
        </div>
      </div>
    </div>
  );
}

interface IncomingProgressCardProps {
  senderName: string;
  progress: TransferProgress | null;
  completed: TransferSummary | null;
  onOpenDownloads: () => void;
  onDismiss: () => void;
}

export function IncomingProgressCard({
  senderName,
  progress,
  completed,
  onOpenDownloads,
  onDismiss,
}: IncomingProgressCardProps) {
  const pct =
    completed !== null
      ? 100
      : progress && progress.total_bytes > 0
        ? Math.min(100, (progress.bytes_copied / progress.total_bytes) * 100)
        : 0;
  const mbPerSec =
    progress && progress.elapsed_ms > 0
      ? progress.bytes_copied / 1_000_000 / (progress.elapsed_ms / 1000)
      : (completed?.throughput_mb_s ?? 0);

  return (
    <div className="fixed bottom-10 left-64 z-40 w-88 rounded-xl bg-[#18181b] border border-emerald-500/40 shadow-2xl p-3.5 space-y-2.5">
      <div className="flex items-center justify-between">
        <span className="text-xs font-semibold text-zinc-100">
          {completed ? `Received from ${senderName}` : `Receiving from ${senderName}...`}
        </span>
        <button
          onClick={onDismiss}
          className="text-zinc-500 hover:text-zinc-200 cursor-pointer"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
      <div className="w-full h-1.5 rounded-full bg-zinc-800 overflow-hidden">
        <div
          className="h-full bg-emerald-400 transition-all duration-100"
          style={{ width: `${pct}%` }}
        />
      </div>
      {completed ? (
        <div className="flex items-center justify-between pt-0.5">
          <span className="text-[11px] font-mono text-zinc-400">
            {completed.files_transferred.toLocaleString()} files (
            {formatBytes(completed.bytes_transferred)})
          </span>
          <button
            onClick={onOpenDownloads}
            className="h-7 px-2.5 rounded-md text-[11px] font-medium flex items-center gap-1 bg-emerald-600/20 border border-emerald-500/40 text-emerald-300 hover:bg-emerald-600/30 cursor-pointer"
          >
            <FolderOpen className="w-3 h-3" />
            <span>Open Downloads/FastFS</span>
          </button>
        </div>
      ) : (
        <div className="flex items-center justify-between text-[11px] font-mono text-zinc-400">
          <span>
            {progress
              ? `${formatBytes(progress.bytes_copied)} / ${formatBytes(progress.total_bytes)}`
              : "Connecting..."}
          </span>
          <span className="text-emerald-400">{mbPerSec.toFixed(1)} MB/s</span>
        </div>
      )}
    </div>
  );
}

export interface UploadedFeedItem {
  file_name: string;
  bytes_written: number;
}

interface QrWebDropModalProps {
  info: WebDropInfo;
  uploadedFiles: UploadedFeedItem[];
  receivedTexts: string[];
  selectedCount: number;
  requirePin: boolean;
  onTogglePin: (val: boolean) => void;
  onAddSelected: () => void;
  onPushText: (text: string) => void;
  onCopyText: (text: string) => void;
  onCopyUrl: () => void;
  onOpenDownloads: () => void;
  onStopSharing: () => void;
  onClose: () => void;
}

export function QrWebDropModal({
  info,
  uploadedFiles,
  receivedTexts,
  selectedCount,
  requirePin,
  onTogglePin,
  onAddSelected,
  onPushText,
  onCopyText,
  onCopyUrl,
  onOpenDownloads,
  onStopSharing,
  onClose,
}: QrWebDropModalProps) {
  const [textDraft, setTextDraft] = useState("");
  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[520px] max-w-full rounded-xl bg-[#18181b] border border-zinc-700 shadow-2xl p-5 space-y-4"
      >
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <div className="w-8 h-8 rounded-lg bg-sky-500/15 border border-sky-500/30 flex items-center justify-center">
              <QrCode className="w-4 h-4 text-sky-400" />
            </div>
            <div>
              <h2 className="text-sm font-semibold text-zinc-100">Phone / QR Web Drop</h2>
              <p className="text-[11px] text-zinc-400">
                Scan with iOS or Android camera — zero app install required
              </p>
            </div>
          </div>
          <button onClick={onClose} className="text-zinc-500 hover:text-zinc-200 cursor-pointer">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="flex gap-4 items-start">
          {/* High-contrast white quiet-zone card for instant phone camera focus */}
          <div
            className="shrink-0 bg-white p-3 rounded-xl shadow-md"
            dangerouslySetInnerHTML={{ __html: info.qr_svg }}
          />

          <div className="flex-1 min-w-0 space-y-3">
            <div className="space-y-1">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-medium uppercase tracking-wider text-zinc-500">
                  LAN Session URL
                </span>
                <label className="flex items-center gap-1.5 text-[11px] text-zinc-300 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={requirePin}
                    onChange={(e) => onTogglePin(e.target.checked)}
                    className="accent-sky-500"
                  />
                  <span>Require PIN</span>
                </label>
              </div>
              <div className="flex items-center gap-1.5 bg-[#09090b] border border-zinc-800 rounded-md px-2.5 py-1.5">
                <span className="text-xs font-mono text-sky-300 truncate flex-1">{info.url}</span>
                <button
                  onClick={onCopyUrl}
                  title="Copy URL"
                  className="p-1 rounded text-zinc-400 hover:text-zinc-100 hover:bg-zinc-800 cursor-pointer shrink-0"
                >
                  <Copy className="w-3.5 h-3.5" />
                </button>
              </div>
              {info.pin && (
                <div className="flex items-center justify-between rounded-md bg-amber-500/10 border border-amber-500/30 px-2.5 py-1 text-xs">
                  <span className="text-amber-200">Session PIN</span>
                  <span className="font-mono font-bold tracking-[0.25em] text-amber-300">
                    {info.pin}
                  </span>
                </div>
              )}
            </div>

            <div className="space-y-1.5">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-medium uppercase tracking-wider text-zinc-500">
                  Shared for Download ({info.shared_items.length})
                </span>
                {selectedCount > 0 && (
                  <button
                    onClick={onAddSelected}
                    className="text-[11px] flex items-center gap-1 text-sky-400 hover:text-sky-300 cursor-pointer"
                  >
                    <Plus className="w-3 h-3" />
                    <span>Share {selectedCount} selected</span>
                  </button>
                )}
              </div>
              <div className="max-h-24 overflow-y-auto rounded-md bg-[#09090b] border border-zinc-800 p-2 space-y-1">
                {info.shared_items.length === 0 ? (
                  <div className="text-[11px] text-zinc-500 italic">
                    Receive-only mode (phone can upload to Downloads/FastFS)
                  </div>
                ) : (
                  info.shared_items.map((item) => (
                    <div
                      key={item.id}
                      className="flex items-center justify-between text-xs text-zinc-300 gap-2"
                    >
                      <span className="truncate font-mono">{item.name}</span>
                      <span className="text-[10px] text-neutral-500 shrink-0">
                        {item.is_dir ? ".zip" : formatBytes(item.size_bytes)}
                      </span>
                    </div>
                  ))
                )}
              </div>
            </div>
          </div>
        </div>

        {/* Live Phone Uploads Feed */}
        <div className="space-y-1.5">
          <div className="flex items-center justify-between">
            <span className="text-[11px] font-medium uppercase tracking-wider text-zinc-500 flex items-center gap-1.5">
              <Upload className="w-3 h-3 text-emerald-400" />
              Uploaded from Phone ({uploadedFiles.length})
            </span>
            <button
              onClick={onOpenDownloads}
              className="text-[11px] flex items-center gap-1 text-emerald-400 hover:text-emerald-300 cursor-pointer"
            >
              <FolderOpen className="w-3 h-3" />
              <span>Open Downloads/FastFS</span>
            </button>
          </div>
          <div className="max-h-24 overflow-y-auto rounded-md bg-[#09090b] border border-zinc-800 p-2 space-y-1">
            {uploadedFiles.length === 0 ? (
              <div className="text-[11px] text-zinc-500 italic">
                Waiting for uploads from mobile browser...
              </div>
            ) : (
              uploadedFiles.map((f, i) => (
                <div
                  key={`${f.file_name}-${i}`}
                  className="flex items-center justify-between text-xs text-emerald-300"
                >
                  <span className="truncate font-mono">{f.file_name}</span>
                  <span className="text-[10px] font-mono text-zinc-400 shrink-0">
                    {formatBytes(f.bytes_written)}
                  </span>
                </div>
              ))
            )}
          </div>
        </div>

        {/* LAN Clipboard / Text Share */}
        <div className="space-y-1.5">
          <span className="text-[11px] font-medium uppercase tracking-wider text-zinc-500">
            LAN Clipboard / Text Share
          </span>
          <div className="flex items-center gap-1.5">
            <input
              type="text"
              value={textDraft}
              onChange={(e) => setTextDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && textDraft.trim()) {
                  onPushText(textDraft.trim());
                  setTextDraft("");
                }
              }}
              placeholder="Send a link or snippet to connected phone..."
              className="flex-1 h-8 px-2.5 rounded-md bg-[#09090b] border border-zinc-800 text-xs text-zinc-100 placeholder-zinc-500 outline-none focus:border-blue-500"
            />
            <button
              type="button"
              onClick={() => {
                if (!textDraft.trim()) return;
                onPushText(textDraft.trim());
                setTextDraft("");
              }}
              className="h-8 px-3 rounded-md text-xs font-medium bg-[#2563eb] text-white hover:bg-[#1d4ed8] cursor-pointer"
            >
              Send
            </button>
          </div>
          {receivedTexts.length > 0 && (
            <div className="max-h-20 overflow-y-auto rounded-md bg-[#09090b] border border-zinc-800 p-2 space-y-1">
              {receivedTexts.map((txt, idx) => (
                <div key={idx} className="flex items-center justify-between gap-2 text-xs">
                  <span className="truncate text-zinc-200 font-mono" title={txt}>
                    {txt}
                  </span>
                  <button
                    type="button"
                    onClick={() => onCopyText(txt)}
                    className="px-1.5 py-0.5 rounded bg-zinc-800 text-[10px] text-zinc-300 hover:bg-zinc-700 shrink-0 cursor-pointer"
                  >
                    Copy
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="flex justify-end gap-2 pt-1 border-t border-zinc-800">
          <button
            type="button"
            onClick={onClose}
            className="h-8 px-3 rounded-md text-xs bg-zinc-800 text-zinc-300 hover:bg-zinc-700 cursor-pointer"
          >
            Hide (Keep Active)
          </button>
          <button
            type="button"
            onClick={onStopSharing}
            className="h-8 px-3.5 rounded-md text-xs font-medium bg-rose-600/90 text-white hover:bg-rose-500 cursor-pointer"
          >
            Stop Sharing
          </button>
        </div>
      </div>
    </div>
  );
}
