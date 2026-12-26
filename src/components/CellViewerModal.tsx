// 单元格详情查看 / 编辑弹窗（对标 Navicat 备注 / JSON 查看器）
import { useEffect, useState } from "react";
import { Check, Code2, Copy, FileText, X } from "lucide-react";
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
                {text.length.toLocaleString()} 字符
              </span>
            )}
          </h2>
          <button className="icon-btn" onClick={onClose} aria-label="关闭">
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
                {prettyMode ? "已格式化 JSON" : "格式化 JSON"}
              </button>
            )}
            {editable && currentPretty && !isNull && (
              <button className="btn xs" onClick={handleFormatInEditor}>
                <Code2 size={12} />
                美化 JSON
              </button>
            )}
            {editable && (
              <label className="null-toggle" style={{ fontSize: 12 }}>
                <input
                  type="checkbox"
                  checked={isNull}
                  onChange={(e) => setIsNull(e.target.checked)}
                />
                设为 NULL
              </label>
            )}
            <button
              className="btn xs"
              style={{ marginLeft: "auto" }}
              onClick={() => void handleCopy()}
            >
              {copied ? <Check size={12} /> : <Copy size={12} />}
              {copied ? "已复制" : "复制内容"}
            </button>
          </div>

          {editable ? (
            <textarea
              className="cell-viewer-textarea mono"
              value={isNull ? "" : text}
              placeholder={isNull ? "NULL" : "输入字段值…"}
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
            {editable ? "取消" : "关闭"}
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
              应用到草稿
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
