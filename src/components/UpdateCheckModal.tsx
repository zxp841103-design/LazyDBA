import { useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowUpCircle,
  CheckCircle2,
  Download,
  ExternalLink,
  Loader2,
  RefreshCw,
  X,
} from "lucide-react";
import { backend, type LatestReleaseInfo } from "../services/backend";
import { useLocale } from "../i18n/context";
import { cleanErr } from "../utils/sqlSafety";

interface UpdateCheckModalProps {
  onClose: () => void;
}

type UpdateState =
  | { phase: "checking"; currentVersion: string }
  | {
      phase: "signed-available";
      currentVersion: string;
      version: string;
      notes: string;
      date?: string;
      install: (onProgress: (downloaded: number, total?: number) => void) => Promise<void>;
    }
  | { phase: "github-available"; info: LatestReleaseInfo }
  | { phase: "up-to-date"; currentVersion: string; latestVersion?: string; mode: "signed" | "github" }
  | { phase: "installing"; currentVersion: string; version: string; downloaded: number; total?: number }
  | { phase: "error"; currentVersion: string; message: string };

export default function UpdateCheckModal({ onClose }: UpdateCheckModalProps) {
  const { tr, locale } = useLocale();
  const isEn = locale === "en";
  const [state, setState] = useState<UpdateState>({ phase: "checking", currentVersion: "" });

  async function runCheck() {
    let currentVersion = "";
    try {
      currentVersion = await backend.appVersion();
    } catch {
      currentVersion = "0.1.0";
    }
    setState({ phase: "checking", currentVersion });

    // 1. 优先尝试 Tauri 官方签名自动更新器（当安装包内嵌签名公钥与 latest.json 时生效）
    try {
      const { check } = await import("@tauri-apps/plugin-updater");
      const update = await check();
      if (update) {
        setState({
          phase: "signed-available",
          currentVersion: update.currentVersion || currentVersion,
          version: update.version,
          notes: update.body ?? "",
          date: update.date,
          install: async (onProgress) => {
            let downloaded = 0;
            let total: number | undefined;
            await update.downloadAndInstall((event) => {
              if (event.event === "Started") {
                total = event.data.contentLength;
                onProgress(0, total);
              } else if (event.event === "Progress") {
                downloaded += event.data.chunkLength;
                onProgress(downloaded, total);
              } else if (event.event === "Finished") {
                onProgress(total ?? downloaded, total);
              }
            });
            const { relaunch } = await import("@tauri-apps/plugin-process");
            await relaunch();
          },
        });
        return;
      }
      setState({ phase: "up-to-date", currentVersion, mode: "signed" });
      return;
    } catch {
      // 未配置签名公钥的社区构建自动回退到 GitHub Releases API 检查
    }

    // 2. 回退：通过 GitHub Releases API 检查最新版本
    try {
      const info = await backend.appCheckGithubRelease();
      if (info.hasUpdate) {
        setState({ phase: "github-available", info });
      } else {
        setState({
          phase: "up-to-date",
          currentVersion: info.currentVersion,
          latestVersion: info.latestVersion,
          mode: "github",
        });
      }
    } catch (e) {
      setState({ phase: "error", currentVersion, message: cleanErr(e) });
    }
  }

  useEffect(() => {
    void runCheck();
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && state.phase !== "installing") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, state.phase]);

  async function handleSignedInstall() {
    if (state.phase !== "signed-available") return;
    const { currentVersion, version, install } = state;
    setState({ phase: "installing", currentVersion, version, downloaded: 0 });
    try {
      await install((downloaded, total) => {
        setState({ phase: "installing", currentVersion, version, downloaded, total });
      });
    } catch (e) {
      setState({ phase: "error", currentVersion, message: cleanErr(e) });
    }
  }

  async function openReleaseUrl(url: string) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("plugin:opener|open_url", { url });
    } catch {
      window.open(url, "_blank", "noopener,noreferrer");
    }
  }

  return (
    <div className="modal-backdrop" onClick={() => state.phase !== "installing" && onClose()}>
      <div className="modal" style={{ maxWidth: 520 }} onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <ArrowUpCircle size={16} />
            <h3>{tr("检查应用更新", "Check for Updates")}</h3>
          </div>
          <button
            className="icon-btn"
            disabled={state.phase === "installing"}
            onClick={onClose}
            title={tr("关闭 (Esc)", "Close (Esc)")}
          >
            <X size={16} />
          </button>
        </div>

        <div className="modal-body" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          {state.phase === "checking" && (
            <div style={{ display: "flex", alignItems: "center", gap: 10, padding: "12px 0" }}>
              <Loader2 size={18} className="spin" />
              <span>
                {isEn
                  ? `Checking for updates (current: v${state.currentVersion || "…"})…`
                  : `正在检查最新版本（当前：v${state.currentVersion || "…"}）…`}
              </span>
            </div>
          )}

          {state.phase === "up-to-date" && (
            <div style={{ display: "flex", alignItems: "flex-start", gap: 10, padding: "8px 0" }}>
              <CheckCircle2 size={18} style={{ color: "var(--accent)", flexShrink: 0, marginTop: 2 }} />
              <div>
                <strong>
                  {isEn
                    ? `LazyDBA v${state.currentVersion} is up to date.`
                    : `当前已是最新版本（v${state.currentVersion}）。`}
                </strong>
                <div className="muted" style={{ fontSize: 12, marginTop: 4 }}>
                  {state.mode === "signed"
                    ? tr("已通过签名更新通道校验。", "Verified via signed auto-update channel.")
                    : tr("已通过 GitHub Releases 检查。", "Checked via GitHub Releases.")}
                </div>
              </div>
            </div>
          )}

          {state.phase === "signed-available" && (
            <>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <ArrowUpCircle size={18} style={{ color: "var(--accent)" }} />
                <strong>
                  {isEn
                    ? `New version available: v${state.version} (current v${state.currentVersion})`
                    : `发现新版本：v${state.version}（当前 v${state.currentVersion}）`}
                </strong>
              </div>
              {state.notes && (
                <pre className="update-notes-box">{state.notes.slice(0, 2000)}</pre>
              )}
            </>
          )}

          {state.phase === "github-available" && (
            <>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <ArrowUpCircle size={18} style={{ color: "var(--accent)" }} />
                <strong>
                  {isEn
                    ? `New release available: v${state.info.latestVersion} (current v${state.info.currentVersion})`
                    : `发现新版本：v${state.info.latestVersion}（当前 v${state.info.currentVersion}）`}
                </strong>
              </div>
              <div className="muted" style={{ fontSize: 12 }}>
                {tr(
                  "当前为社区未签名构建，请前往 GitHub Releases 下载安装包覆盖更新，或使用命令行安装脚本一键升级。",
                  "This is an unsigned community build. Download the installer from GitHub Releases or upgrade via the CLI installer.",
                )}
              </div>
              {state.info.notes && (
                <pre className="update-notes-box">{state.info.notes.slice(0, 2000)}</pre>
              )}
            </>
          )}

          {state.phase === "installing" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8, padding: "8px 0" }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <Loader2 size={16} className="spin" />
                <span>
                  {isEn
                    ? `Downloading and installing v${state.version}…`
                    : `正在下载并安装 v${state.version}…`}
                </span>
              </div>
              {state.total && state.total > 0 && (
                <div className="muted mono" style={{ fontSize: 12 }}>
                  {Math.min(100, Math.round((state.downloaded / state.total) * 100))}% (
                  {(state.downloaded / 1024 / 1024).toFixed(1)} / {(state.total / 1024 / 1024).toFixed(1)} MB)
                </div>
              )}
            </div>
          )}

          {state.phase === "error" && (
            <div className="notice notice-error">
              <AlertTriangle size={15} />
              <span>{state.message}</span>
            </div>
          )}
        </div>

        <div className="modal-foot" style={{ justifyContent: "space-between" }}>
          <button
            className="btn xs"
            disabled={state.phase === "checking" || state.phase === "installing"}
            onClick={() => void runCheck()}
          >
            <RefreshCw size={12} />
            {tr("重新检查", "Recheck")}
          </button>
          <div style={{ display: "flex", gap: 8 }}>
            {state.phase === "signed-available" && (
              <button className="btn primary" onClick={() => void handleSignedInstall()}>
                <Download size={13} />
                {tr("立即更新并重启", "Install & Restart")}
              </button>
            )}
            {state.phase === "github-available" && (
              <button
                className="btn primary"
                onClick={() => void openReleaseUrl(state.info.releaseUrl)}
              >
                <ExternalLink size={13} />
                {tr("前往下载新版本", "Download Release")}
              </button>
            )}
            <button
              className="btn"
              disabled={state.phase === "installing"}
              onClick={onClose}
            >
              {tr("关闭", "Close")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
