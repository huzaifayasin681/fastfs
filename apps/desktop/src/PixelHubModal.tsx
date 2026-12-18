import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  BatteryCharging,
  Bell,
  Camera,
  Download,
  File,
  Folder,
  MonitorSmartphone,
  QrCode,
  RefreshCw,
  Smartphone,
  Terminal,
  Wifi,
  X,
} from "lucide-react";
import type {
  AndroidDeviceInfo,
  AndroidFileEntry,
  CameraSyncReport,
  PairingBundle,
} from "./types";
import { formatBytes } from "./utils";

interface PixelHubModalProps {
  currentLocalDir: string;
  onToast: (msg: string) => void;
  onClose: () => void;
}

export default function PixelHubModal({
  currentLocalDir,
  onToast,
  onClose,
}: PixelHubModalProps) {
  const [devices, setDevices] = useState<AndroidDeviceInfo[]>([]);
  const [selectedSerial, setSelectedSerial] = useState<string>("");
  const [wirelessOnline, setWirelessOnline] = useState<boolean>(false);
  const [daemonHostIp, setDaemonHostIp] = useState<string>("");
  const [tab, setTab] = useState<"controls" | "files" | "pair" | "logcat">("controls");
  const [loading, setLoading] = useState(true);
  const [busyMsg, setBusyMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [remotePath, setRemotePath] = useState("/sdcard");
  const [remoteEntries, setRemoteEntries] = useState<AndroidFileEntry[]>([]);
  const [pairingQr, setPairingQr] = useState<PairingBundle | null>(null);
  const [logcatText, setLogcatText] = useState<string>("");

  const refreshDevices = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [list, health] = await Promise.all([
        invoke<AndroidDeviceInfo[]>("get_android_devices").catch(() => [] as AndroidDeviceInfo[]),
        invoke<{
          host_ip: string;
          bt_connected: boolean;
          latest_telemetry: { last_updated_unix_secs: number } | null;
        } | null>("get_ecosystem_health").catch(() => null),
      ]);
      setDevices(list);
      if (list.length > 0 && !list.some((d) => d.serial === selectedSerial)) {
        setSelectedSerial(list[0].serial);
      }
      if (health) {
        setDaemonHostIp(health.host_ip);
        const now = Math.floor(Date.now() / 1000);
        const recent =
          health.latest_telemetry !== null &&
          now - health.latest_telemetry.last_updated_unix_secs < 120;
        setWirelessOnline(Boolean(health.bt_connected || recent));
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [selectedSerial]);

  useEffect(() => {
    void refreshDevices();
  }, [refreshDevices]);

  const activeDevice = devices.find((d) => d.serial === selectedSerial) ?? devices[0] ?? null;

  const loadRemoteDir = useCallback(
    async (path: string) => {
      if (!activeDevice) return;
      setBusyMsg(`Listing ${path}...`);
      setError(null);
      try {
        const items = await invoke<AndroidFileEntry[]>("list_pixel_dir", {
          serial: activeDevice.serial,
          remotePath: path,
        });
        setRemotePath(path);
        setRemoteEntries(items);
      } catch (err) {
        setError(String(err));
      } finally {
        setBusyMsg(null);
      }
    },
    [activeDevice],
  );

  const handleLoadPairingQr = async () => {
    setError(null);
    try {
      const bundle = await invoke<PairingBundle>("create_pixel_pairing_qr");
      setPairingQr(bundle);
      setTab("pair");
    } catch (err) {
      setError(String(err));
    }
  };

  const handleLoadLogcat = async () => {
    if (!activeDevice) return;
    setBusyMsg("Reading logcat...");
    setError(null);
    try {
      const text = await invoke<string>("read_pixel_logcat", {
        serial: activeDevice.serial,
        lines: 120,
      });
      setLogcatText(text);
      setTab("logcat");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyMsg(null);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-4"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[760px] max-w-full max-h-[86vh] flex flex-col rounded-xl bg-[#252526] border border-[#3a3a3d] shadow-2xl overflow-hidden text-neutral-200"
      >
        {/* Header */}
        <div className="px-4 py-3 border-b border-[#333336] flex items-center justify-between">
          <div className="flex items-center gap-2.5">
            <Smartphone className="w-4 h-4 text-neutral-300" />
            <div>
              <h2 className="text-sm font-semibold text-neutral-100">
                Ubuntu ↔ Pixel 9 Continuity Hub
              </h2>
              <p className="text-[11px] text-neutral-400">
                Wireless ADB, Screen Mirror, Screenshot→Clipboard, Camera Sync &amp; QR Continuity
              </p>
            </div>
          </div>
          <div className="flex items-center gap-2">
            <button
              onClick={() => void refreshDevices()}
              className="h-7 px-2 rounded-md text-xs flex items-center gap-1 bg-[#1e1e1e] border border-[#333336] text-neutral-300 hover:bg-[#323235] cursor-pointer"
            >
              <RefreshCw className={`w-3.5 h-3.5 ${loading ? "animate-spin" : ""}`} />
              <span>Refresh</span>
            </button>
            <button onClick={onClose} className="text-neutral-400 hover:text-neutral-100 cursor-pointer">
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Tabs */}
        <div className="px-4 py-2 bg-[#1e1e1e] border-b border-[#333336] flex items-center gap-1.5 text-xs">
          <button
            onClick={() => setTab("controls")}
            className={`px-2.5 py-1 rounded-md cursor-pointer ${
              tab === "controls"
                ? "bg-[#2563eb] text-white"
                : "bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d]"
            }`}
          >
            Device &amp; Actions
          </button>
          <button
            onClick={() => {
              setTab("files");
              if (activeDevice) void loadRemoteDir(remotePath);
            }}
            disabled={!activeDevice}
            className={`px-2.5 py-1 rounded-md cursor-pointer disabled:opacity-40 ${
              tab === "files"
                ? "bg-[#2563eb] text-white"
                : "bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d]"
            }`}
          >
            Browse /sdcard
          </button>
          <button
            onClick={() => void handleLoadPairingQr()}
            className={`px-2.5 py-1 rounded-md cursor-pointer ${
              tab === "pair"
                ? "bg-[#2563eb] text-white"
                : "bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d]"
            }`}
          >
            Pair Continuity QR
          </button>
          <button
            onClick={() => void handleLoadLogcat()}
            disabled={!activeDevice}
            className={`px-2.5 py-1 rounded-md cursor-pointer disabled:opacity-40 ${
              tab === "logcat"
                ? "bg-[#2563eb] text-white"
                : "bg-[#2d2d30] text-neutral-300 hover:bg-[#3a3a3d]"
            }`}
          >
            Logcat
          </button>
        </div>

        {error && (
          <div className="px-4 py-2 bg-red-500/15 border-b border-red-500/30 text-xs text-red-300">
            {error}
          </div>
        )}
        {busyMsg && (
          <div className="px-4 py-1.5 bg-[#1e1e1e] border-b border-[#333336] text-xs font-mono text-neutral-400">
            {busyMsg}
          </div>
        )}

        {/* Body */}
        <div className="flex-1 overflow-y-auto p-4 bg-[#181818] space-y-4">
          {tab === "controls" && (
            <>
              {wirelessOnline && (
                <div className="rounded-lg bg-emerald-500/10 border border-emerald-500/30 p-3.5 flex items-center justify-between gap-3">
                  <div className="flex items-center gap-2.5">
                    <Smartphone className="w-4 h-4 text-emerald-400 shrink-0" />
                    <div>
                      <div className="text-xs font-semibold text-emerald-300">
                        Pixel 9 Connected Wirelessly (Bluetooth + Turbo Wi-Fi)
                      </div>
                      <div className="text-[11px] text-neutral-400">
                        Continuity Hub active on {daemonHostIp || "LAN"}:45896 — Universal
                        Clipboard, Remote, Ubuntu File Browser &amp; Raw File Streaming ready.
                      </div>
                    </div>
                  </div>
                  <span className="px-2 py-0.5 rounded bg-emerald-500/20 text-[10px] font-mono text-emerald-300 shrink-0">
                    ONLINE
                  </span>
                </div>
              )}

              {devices.length === 0 ? (
                wirelessOnline ? (
                  <div className="rounded-lg bg-[#222224] border border-[#333336] p-4 text-xs text-neutral-400">
                    Wireless Continuity is active with no cable required. (Plug in USB-C or enable
                    Wireless ADB only if you also want <strong className="text-neutral-200">scrcpy</strong>{" "}
                    Screen Mirroring or <strong className="text-neutral-200">Logcat</strong>.)
                  </div>
                ) : (
                <div className="rounded-lg bg-[#222224] border border-[#333336] p-5 text-center space-y-2">
                  <Smartphone className="w-8 h-8 text-neutral-500 mx-auto" />
                  <div className="text-sm font-medium text-neutral-200">
                    No Pixel / Android device detected via ADB
                  </div>
                  <p className="text-xs text-neutral-400 max-w-md mx-auto">
                    Open the <strong>FastFS</strong> app on your Pixel 9 to auto-connect wirelessly
                    over Bluetooth + Turbo Wi-Fi, or connect USB-C for Screen Mirroring &amp; ADB.
                  </p>
                </div>
                )
              ) : (
                activeDevice && (
                  <>
                    {/* Live Telemetry Card */}
                    <div className="rounded-lg bg-[#222224] border border-[#333336] p-4 flex items-center justify-between gap-4">
                      <div className="space-y-1">
                        <div className="flex items-center gap-2">
                          <span className="text-sm font-semibold text-neutral-100">
                            {activeDevice.model}
                          </span>
                          <span className="px-1.5 py-0.5 rounded bg-[#2e2e33] text-[10px] font-mono uppercase text-neutral-300">
                            {activeDevice.transport}
                          </span>
                        </div>
                        <div className="text-[11px] font-mono text-neutral-400">
                          Serial: {activeDevice.serial}
                          {activeDevice.wifi_ip ? ` • Wi-Fi: ${activeDevice.wifi_ip}` : ""}
                        </div>
                      </div>
                      <div className="flex items-center gap-4 text-xs font-mono">
                        {activeDevice.battery_percent !== null && (
                          <div className="flex items-center gap-1.5 text-neutral-200">
                            <BatteryCharging className="w-4 h-4 text-neutral-400" />
                            <span>
                              {activeDevice.battery_percent}%
                              {activeDevice.is_charging ? " ⚡" : ""}
                            </span>
                          </div>
                        )}
                        {activeDevice.storage_free_bytes !== null && (
                          <div className="text-neutral-400">
                            Free: {formatBytes(activeDevice.storage_free_bytes)}
                          </div>
                        )}
                      </div>
                    </div>

                    {/* Action Grid */}
                    <div className="grid grid-cols-2 sm:grid-cols-3 gap-2.5 text-xs">
                      <button
                        onClick={() => {
                          void invoke("mirror_pixel_screen", { serial: activeDevice.serial })
                            .then(() => onToast("Launched Pixel 9 Mirror (scrcpy)"))
                            .catch((err) => setError(String(err)));
                        }}
                        className="p-3 rounded-lg bg-[#222224] hover:bg-[#2a2d34] border border-[#333336] flex flex-col items-start gap-1.5 cursor-pointer"
                      >
                        <MonitorSmartphone className="w-4 h-4 text-[#60a5fa]" />
                        <span className="font-medium text-neutral-100">Mirror Screen</span>
                        <span className="text-[11px] text-neutral-500">Low-latency scrcpy</span>
                      </button>

                      <button
                        onClick={() => {
                          setBusyMsg("Capturing Pixel 9 screenshot...");
                          void invoke<string>("capture_pixel_screenshot", {
                            serial: activeDevice.serial,
                          })
                            .then(() => onToast("Pixel 9 screenshot copied to Ubuntu clipboard!"))
                            .catch((err) => setError(String(err)))
                            .finally(() => setBusyMsg(null));
                        }}
                        className="p-3 rounded-lg bg-[#222224] hover:bg-[#2a2d34] border border-[#333336] flex flex-col items-start gap-1.5 cursor-pointer"
                      >
                        <Camera className="w-4 h-4 text-neutral-300" />
                        <span className="font-medium text-neutral-100">Grab Screenshot</span>
                        <span className="text-[11px] text-neutral-500">Save + Ctrl+V ready</span>
                      </button>

                      <button
                        onClick={() => {
                          setBusyMsg("Syncing new Camera Roll photos...");
                          void invoke<CameraSyncReport>("sync_pixel_camera", {
                            serial: activeDevice.serial,
                          })
                            .then((rep) =>
                              onToast(
                                `Synced ${rep.synced_files} new photo(s) (${rep.skipped_existing} already backed up)`,
                              ),
                            )
                            .catch((err) => setError(String(err)))
                            .finally(() => setBusyMsg(null));
                        }}
                        className="p-3 rounded-lg bg-[#222224] hover:bg-[#2a2d34] border border-[#333336] flex flex-col items-start gap-1.5 cursor-pointer"
                      >
                        <Download className="w-4 h-4 text-neutral-300" />
                        <span className="font-medium text-neutral-100">Sync Camera Roll</span>
                        <span className="text-[11px] text-neutral-500">To ~/Pictures/Pixel9</span>
                      </button>

                      <button
                        onClick={() => {
                          setBusyMsg("Switching Pixel 9 to Wireless ADB...");
                          void invoke<string>("enable_pixel_wireless_adb", {
                            serial: activeDevice.serial,
                          })
                            .then((ep) => {
                              onToast(`Wireless ADB connected at ${ep} — you can unplug USB!`);
                              void refreshDevices();
                            })
                            .catch((err) => setError(String(err)))
                            .finally(() => setBusyMsg(null));
                        }}
                        className="p-3 rounded-lg bg-[#222224] hover:bg-[#2a2d34] border border-[#333336] flex flex-col items-start gap-1.5 cursor-pointer"
                      >
                        <Wifi className="w-4 h-4 text-neutral-300" />
                        <span className="font-medium text-neutral-100">Enable Wireless ADB</span>
                        <span className="text-[11px] text-neutral-500">Unplug USB-C cable</span>
                      </button>

                      <button
                        onClick={() => {
                          void invoke("ring_pixel_device", { serial: activeDevice.serial })
                            .then(() => onToast("Pinged & woke Pixel 9"))
                            .catch((err) => setError(String(err)));
                        }}
                        className="p-3 rounded-lg bg-[#222224] hover:bg-[#2a2d34] border border-[#333336] flex flex-col items-start gap-1.5 cursor-pointer"
                      >
                        <Bell className="w-4 h-4 text-neutral-300" />
                        <span className="font-medium text-neutral-100">Find / Ring Pixel</span>
                        <span className="text-[11px] text-neutral-500">Wake &amp; chime alert</span>
                      </button>

                      <button
                        onClick={() => void handleLoadLogcat()}
                        className="p-3 rounded-lg bg-[#222224] hover:bg-[#2a2d34] border border-[#333336] flex flex-col items-start gap-1.5 cursor-pointer"
                      >
                        <Terminal className="w-4 h-4 text-neutral-300" />
                        <span className="font-medium text-neutral-100">Live Logcat</span>
                        <span className="text-[11px] text-neutral-500">Android debug tail</span>
                      </button>
                    </div>
                  </>
                )
              )}
            </>
          )}

          {tab === "files" && activeDevice && (
            <div className="space-y-2">
              <div className="flex items-center justify-between text-xs font-mono text-neutral-400">
                <span>{remotePath}</span>
                {remotePath !== "/sdcard" && (
                  <button
                    onClick={() => {
                      const up = remotePath.split("/").slice(0, -1).join("/") || "/sdcard";
                      void loadRemoteDir(up);
                    }}
                    className="px-2 py-0.5 rounded bg-[#2d2d30] text-neutral-200 hover:bg-[#3a3a3d] cursor-pointer"
                  >
                    Up
                  </button>
                )}
              </div>
              <div className="divide-y divide-[#262626] rounded-lg border border-[#333336] overflow-hidden">
                {remoteEntries.map((entry) => (
                  <div
                    key={entry.path}
                    className="px-3 py-2 flex items-center justify-between gap-2 text-xs bg-[#222224] hover:bg-[#2a2d34]"
                  >
                    <button
                      onClick={() => {
                        if (entry.is_dir) void loadRemoteDir(entry.path);
                      }}
                      className="flex items-center gap-2 min-w-0 text-left flex-1 cursor-pointer"
                    >
                      {entry.is_dir ? (
                        <Folder className="w-3.5 h-3.5 text-[#60a5fa] shrink-0" />
                      ) : (
                        <File className="w-3.5 h-3.5 text-neutral-400 shrink-0" />
                      )}
                      <span className="truncate text-neutral-100">{entry.name}</span>
                    </button>
                    {!entry.is_dir && (
                      <div className="flex items-center gap-2 shrink-0">
                        <span className="font-mono text-[11px] text-neutral-500">
                          {formatBytes(entry.size_bytes)}
                        </span>
                        <button
                          onClick={() => {
                            setBusyMsg(`Pulling ${entry.name}...`);
                            void invoke<string>("pull_pixel_file", {
                              serial: activeDevice.serial,
                              remotePath: entry.path,
                              localDir: currentLocalDir,
                            })
                              .then(() => onToast(`Pulled "${entry.name}" to current folder`))
                              .catch((err) => setError(String(err)))
                              .finally(() => setBusyMsg(null));
                          }}
                          className="px-2 py-0.5 rounded bg-[#2563eb] text-white text-[11px] hover:bg-[#1d4ed8] cursor-pointer"
                        >
                          Pull Here
                        </button>
                      </div>
                    )}
                  </div>
                ))}
              </div>
            </div>
          )}

          {tab === "pair" && pairingQr && (
            <div className="flex flex-col sm:flex-row items-center gap-5 p-2">
              <div
                className="bg-white p-3 rounded-xl shrink-0"
                dangerouslySetInnerHTML={{ __html: pairingQr.qr_svg }}
              />
              <div className="space-y-2.5 text-xs">
                <div className="flex items-center gap-1.5 text-sm font-semibold text-neutral-100">
                  <QrCode className="w-4 h-4 text-neutral-400" />
                  <span>Scan with Pixel 9 Camera or Companion App</span>
                </div>
                <p className="text-neutral-400 leading-relaxed">
                  Opens the authenticated HMAC-SHA256 Continuity Hub for{" "}
                  <strong className="text-neutral-200">{pairingQr.host_name}</strong>: Universal
                  Clipboard, Browser Link Handoff, Media/Volume Remote, and Screen Lock.
                </p>
                <div className="p-2 rounded bg-[#222224] border border-[#333336] font-mono text-[10px] text-neutral-300 break-all">
                  {pairingQr.pair_url}
                </div>
              </div>
            </div>
          )}

          {tab === "logcat" && (
            <pre className="text-[11px] font-mono text-neutral-300 whitespace-pre-wrap break-all bg-[#141414] border border-[#2e2e2e] rounded-lg p-3 max-h-[55vh] overflow-auto">
              {logcatText || "No logcat output."}
            </pre>
          )}
        </div>
      </div>
    </div>
  );
}
