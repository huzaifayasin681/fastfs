import { useState } from "react";
import { Image as ImageIcon, X } from "lucide-react";
import type { OutputImageFormat } from "./types";

const FORMAT_OPTIONS: Array<{ value: OutputImageFormat; label: string; desc: string }> = [
  { value: "webp", label: "WebP", desc: "Modern web format" },
  { value: "jpg", label: "JPG", desc: "Photos, quality slider" },
  { value: "png", label: "PNG", desc: "Lossless + transparency" },
  { value: "bmp", label: "BMP", desc: "Uncompressed bitmap" },
  { value: "ico", label: "ICO", desc: "Icon (auto ≤256px)" },
  { value: "gif", label: "GIF", desc: "256-color graphics" },
  { value: "tiff", label: "TIFF", desc: "Print / archive" },
];

export interface ImageConvertRequest {
  targetFormat: OutputImageFormat;
  quality: number;
  maxWidth: number | null;
  maxHeight: number | null;
  useSubfolder: boolean;
  overwrite: boolean;
}

interface ImageConverterModalProps {
  sources: string[];
  onStartConvert: (req: ImageConvertRequest) => void;
  onClose: () => void;
}

export function ImageConverterModal({
  sources,
  onStartConvert,
  onClose,
}: ImageConverterModalProps) {
  const [targetFormat, setTargetFormat] = useState<OutputImageFormat>("webp");
  const [quality, setQuality] = useState<number>(88);
  const [resizeEnabled, setResizeEnabled] = useState<boolean>(false);
  const [maxWidth, setMaxWidth] = useState<string>("1920");
  const [maxHeight, setMaxHeight] = useState<string>("1080");
  const [useSubfolder, setUseSubfolder] = useState<boolean>(false);
  const [overwrite, setOverwrite] = useState<boolean>(false);

  const handleSubmit = () => {
    const parsedW = resizeEnabled ? parseInt(maxWidth, 10) : NaN;
    const parsedH = resizeEnabled ? parseInt(maxHeight, 10) : NaN;
    onStartConvert({
      targetFormat,
      quality,
      maxWidth: Number.isFinite(parsedW) && parsedW > 0 ? parsedW : null,
      maxHeight: Number.isFinite(parsedH) && parsedH > 0 ? parsedH : null,
      useSubfolder,
      overwrite,
    });
  };

  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[460px] max-w-full rounded-xl bg-[#252526] border border-[#3a3a3d] shadow-2xl overflow-hidden text-neutral-200"
      >
        <div className="px-4 py-3 border-b border-[#333336] flex items-center justify-between">
          <div className="flex items-center gap-2">
            <ImageIcon className="w-4 h-4 text-neutral-400" />
            <h2 className="text-sm font-semibold text-neutral-100">
              Convert {sources.length === 1 ? "Image" : `${sources.length} Images`}
            </h2>
          </div>
          <button
            onClick={onClose}
            className="text-neutral-400 hover:text-neutral-100 cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-4 space-y-4 text-xs">
          <div>
            <div className="text-[11px] font-medium text-neutral-400 mb-2">Target Format</div>
            <div className="grid grid-cols-4 gap-1.5">
              {FORMAT_OPTIONS.map((fmt) => {
                const active = targetFormat === fmt.value;
                return (
                  <button
                    key={fmt.value}
                    onClick={() => setTargetFormat(fmt.value)}
                    className={`px-2 py-2 rounded-md border text-left transition cursor-pointer ${
                      active
                        ? "bg-[#2563eb] border-[#3b82f6] text-white"
                        : "bg-[#1e1e1e] border-[#333336] text-neutral-300 hover:bg-[#2d2d30]"
                    }`}
                  >
                    <div className="font-semibold text-xs">{fmt.label}</div>
                    <div
                      className={`text-[10px] truncate ${
                        active ? "text-blue-100" : "text-neutral-500"
                      }`}
                    >
                      {fmt.desc}
                    </div>
                  </button>
                );
              })}
            </div>
          </div>

          {targetFormat === "jpg" && (
            <div className="space-y-1.5">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-medium text-neutral-400">JPEG Quality</span>
                <span className="font-mono text-neutral-200">{quality}%</span>
              </div>
              <input
                type="range"
                min={20}
                max={100}
                value={quality}
                onChange={(e) => setQuality(Number(e.target.value))}
                className="w-full accent-[#2563eb]"
              />
            </div>
          )}

          <div className="space-y-2 pt-1 border-t border-[#333336]">
            <label className="flex items-center gap-2 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={resizeEnabled}
                onChange={(e) => setResizeEnabled(e.target.checked)}
                className="accent-[#2563eb]"
              />
              <span className="text-neutral-200">Resize down to max dimensions (keep aspect)</span>
            </label>
            {resizeEnabled && (
              <div className="grid grid-cols-2 gap-2 pl-5">
                <label className="space-y-1">
                  <span className="text-[11px] text-neutral-400">Max Width (px)</span>
                  <input
                    type="number"
                    min={16}
                    value={maxWidth}
                    onChange={(e) => setMaxWidth(e.target.value)}
                    className="w-full h-7 px-2 rounded bg-[#1e1e1e] border border-[#3a3a3d] text-neutral-100 font-mono outline-none focus:border-[#2563eb]"
                  />
                </label>
                <label className="space-y-1">
                  <span className="text-[11px] text-neutral-400">Max Height (px)</span>
                  <input
                    type="number"
                    min={16}
                    value={maxHeight}
                    onChange={(e) => setMaxHeight(e.target.value)}
                    className="w-full h-7 px-2 rounded bg-[#1e1e1e] border border-[#3a3a3d] text-neutral-100 font-mono outline-none focus:border-[#2563eb]"
                  />
                </label>
              </div>
            )}
          </div>

          <div className="space-y-2 pt-1 border-t border-[#333336]">
            <label className="flex items-center gap-2 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={useSubfolder}
                onChange={(e) => setUseSubfolder(e.target.checked)}
                className="accent-[#2563eb]"
              />
              <span className="text-neutral-200">
                Save into <code className="font-mono text-neutral-300">converted/</code> subfolder
              </span>
            </label>
            <label className="flex items-center gap-2 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={overwrite}
                onChange={(e) => setOverwrite(e.target.checked)}
                className="accent-[#2563eb]"
              />
              <span className="text-neutral-400">Overwrite existing output files</span>
            </label>
          </div>
        </div>

        <div className="px-4 py-3 border-t border-[#333336] bg-[#1e1e1e] flex items-center justify-between">
          <span className="text-[11px] text-neutral-500">
            Parallel Rust engine • EXIF/GPS stripped
          </span>
          <div className="flex items-center gap-2">
            <button
              onClick={onClose}
              className="h-8 px-3 rounded-md text-xs bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d] cursor-pointer"
            >
              Cancel
            </button>
            <button
              onClick={handleSubmit}
              className="h-8 px-3.5 rounded-md text-xs font-medium bg-[#2563eb] text-white hover:bg-[#1d4ed8] cursor-pointer"
            >
              Convert to {targetFormat.toUpperCase()}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
