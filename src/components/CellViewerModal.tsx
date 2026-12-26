// 单元格详情查看 / 编辑弹窗（对标 Navicat 备注 / JSON 查看器）
import { useEffect, useState } from "react";
import { Check, Code2, Copy, FileText, X } from "lucide-react";
import { useLocale } from "../i18n/context";
import { tryFormatJson } from "../utils/sqlFormat";

interface CellViewerModalProps {
  title: string;
  value: unknown;
  editable?: boolean;
  onSave?: (next: { isNull: boolean; text: string }) => void;
  onClose: () => void;
}

export default function CellViewerModal({
  title,
  value,
  editable = false,
  onSave,
  onClose,
}: CellViewerModalProps) {
  const { tr, locale } = useLocale();
  const isNullInit = value === null || value === undefined;
  const rawTextInit = isNullInit
    ? ""
    : typeof value === "object"
      ? JSON.stringify(value)
      : String(value);
  const prettyJsonInit = tryFormatJson(value);

  const [isNull, setIsNull] = useState(isNullInit);
  const [text, setText] = useState(rawTextInit);
  const [prettyMode, setPrettyMode] = useState(!!prettyJsonInit && !editable);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const currentPretty = isNull ? null : tryFormatJson(text);
  const displayValue = isNull
    ? "NULL"
    : prettyMode && currentPretty
      ? currentPretty
      : text;

  async function handleCopy() {
    try {
      await navigator.clipboard.writeText(displayValue);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      // ignore
    }
  }

  function handleFormatInEditor() {
    const formatted = tryFormatJson(text);
    if (formatted) {
      setText(formatted);
    }
  }

  return (
    <div className="modal-overlay" onClick={onClose}>
      <div
        className="modal-box cell-viewer-modal"
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2>
            {currentPretty ? <Code2 size={16} /> : <FileText size={16} />}
            <span>{title}</span>
            {isNull && <span className="badge-muted">NULL</span>}
            {!isNull && (
              <span className="badge-muted">
                {locale === "en"
                  ? `${text.length.toLocaleString()} ${text.length === 1 ? "char" : "chars"}`
                  : `${text.length.toLocaleString()} 字符`}
              </span>
            )}
          </h2>
          <button className="icon-btn" onClick={onClose} aria-label={tr("关闭", "Close")}>
            <X size={16} />
          </button>
        </div>

        <div className="modal-body">
          <div className="cell-viewer-toolbar">
            {currentPretty && !editable && (
              <button
                className={`btn xs ${prettyMode ? "primary" : ""}`}
                onClick={() => setPrettyMode((v) => !v)}
              >
                <Code2 size={12} />
                {prettyMode ? tr("已格式化 JSON", "Formatted JSON") : tr("格式化 JSON", "Format JSON")}
              </button>
            )}
            {editable && currentPretty && !isNull && (
              <button className="btn xs" onClick={handleFormatInEditor}>
                <Code2 size={12} />
                {tr("美化 JSON", "Beautify JSON")}
              </button>
            )}
            {editable && (
              <label className="null-toggle" style={{ fontSize: 12 }}>
                <input
                  type="checkbox"
                  checked={isNull}
                  onChange={(e) => setIsNull(e.target.checked)}
                />
                {tr("设为 NULL", "Set as NULL")}
              </label>
            )}
            <button
              className="btn xs"
              style={{ marginLeft: "auto" }}
              onClick={() => void handleCopy()}
            >
              {copied ? <Check size={12} /> : <Copy size={12} />}
              {copied ? tr("已复制", "Copied") : tr("复制内容", "Copy content")}
            </button>
          </div>

          {editable ? (
            <textarea
              className="cell-viewer-textarea mono"
              value={isNull ? "" : text}
              placeholder={isNull ? "NULL" : tr("输入字段值…", "Enter field value…")}
              disabled={isNull}
              spellCheck={false}
              onChange={(e) => setText(e.target.value)}
            />
          ) : (
            <pre className="cell-viewer-pre mono">{displayValue}</pre>
          )}
        </div>

        <div className="modal-footer">
          <button className="btn" onClick={onClose}>
            {editable ? tr("取消", "Cancel") : tr("关闭", "Close")}
          </button>
          {editable && onSave && (
            <button
              className="btn primary"
              onClick={() => {
                onSave({ isNull, text });
                onClose();
              }}
            >
              <Check size={14} />
              {tr("应用到草稿", "Apply to draft")}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
