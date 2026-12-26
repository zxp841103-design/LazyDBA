import { useEffect, useState } from "react";
import { Clock, Key, Plus, RefreshCw, Save, Trash2, X } from "lucide-react";
import { backend, type RedisKeyDetail } from "../services/backend";
import type { ConnectionConfig } from "../types/connection";
import { useLocale } from "../i18n/context";

interface Props {
  cfg: ConnectionConfig;
  keyName: string;
  onDeleted: () => Promise<void>;
  onLog: (sql: string, success: boolean, error?: string) => void;
}

type HashRow = { field: string; value: string };
type ZSetRow = { member: string; score: string };

export default function RedisKeyInspector({ cfg, keyName, onDeleted, onLog }: Props) {
  const { tr, locale } = useLocale();
  const [detail, setDetail] = useState<RedisKeyDetail | null>(null);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [ttlInput, setTtlInput] = useState("-1");

  const [strVal, setStrVal] = useState("");
  const [hashRows, setHashRows] = useState<HashRow[]>([]);
  const [listItems, setListItems] = useState<string[]>([]);
  const [zsetRows, setZsetRows] = useState<ZSetRow[]>([]);

  const partial = Array.isArray(detail?.value) && detail.value.length < detail.size;
  const readOnly = !!cfg.readOnly || partial;

  async function load() {
    setLoading(true);
    setError("");
    try {
      const res = await backend.redisKeyDetail(cfg, keyName);
      setDetail(res);
      setTtlInput(String(res.ttl));
      if (res.keyType === "string") {
        setStrVal(String(res.value ?? ""));
      } else if (res.keyType === "hash" && Array.isArray(res.value)) {
        setHashRows(
          res.value.map((r: { field?: string; value?: string }) => ({
            field: String(r.field ?? ""),
            value: String(r.value ?? ""),
          })),
        );
      } else if ((res.keyType === "list" || res.keyType === "set") && Array.isArray(res.value)) {
        setListItems(res.value.map((v) => String(v ?? "")));
      } else if (res.keyType === "zset" && Array.isArray(res.value)) {
        setZsetRows(
          res.value.map((r: { member?: string; score?: number }) => ({
            member: String(r.member ?? ""),
            score: String(r.score ?? 0),
          })),
        );
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void load();
  }, [cfg.id, keyName]);

  async function handleSave() {
    if (!detail || readOnly || saving || loading || detail.key !== keyName) return;
    if (
      cfg.env === "prod" &&
      !window.confirm(
        locale === "en"
          ? `Production environment (PROD). Save changes to Redis key "${keyName}"?`
          : `当前为生产环境（PROD），确认保存对 Redis Key「${keyName}」的修改吗？`,
      )
    ) {
      return;
    }
    const parsedTtl = Number(ttlInput.trim());
    const ttlChanged = ttlInput.trim() !== String(detail.ttl);
    if (ttlChanged && (!Number.isSafeInteger(parsedTtl) || (parsedTtl !== -1 && parsedTtl < 1))) {
      setError(
        tr(
          "TTL 请输入正整数秒数，或用 -1 表示永不过期",
          "TTL must be a positive integer in seconds, or -1 for no expiration",
        ),
      );
      return;
    }
    let payload: unknown = strVal;
    if (detail.keyType === "hash") {
      payload = hashRows;
    } else if (detail.keyType === "list" || detail.keyType === "set") {
      payload = listItems;
    } else if (detail.keyType === "zset") {
      if (zsetRows.some((row) => !row.score.trim() || !Number.isFinite(Number(row.score)))) {
        setError(tr("每个成员的分数都必须是有效数字", "Every member score must be a valid number"));
        return;
      }
      payload = zsetRows.map((r) => ({
        member: r.member,
        score: Number(r.score),
      }));
    }

    setSaving(true);
    setError("");
    try {
      await backend.redisKeyUpdate(cfg, keyName, detail.keyType, detail.value, payload, ttlChanged ? parsedTtl : undefined);
      onLog(
        locale === "en"
          ? `-- Redis update ${detail.keyType} "${keyName}" (TTL=${parsedTtl})`
          : `-- Redis 更新 ${detail.keyType} "${keyName}" (TTL=${parsedTtl})`,
        true,
      );
      await load();
    } catch (e) {
      setError(String(e));
      onLog(
        locale === "en" ? `-- Redis update "${keyName}"` : `-- Redis 更新 "${keyName}"`,
        false,
        String(e),
      );
    } finally {
      setSaving(false);
    }
  }

  async function handleDelete() {
    if (cfg.readOnly || saving) return;
    if (
      !window.confirm(
        locale === "en"
          ? `Delete Redis key "${keyName}"? This action cannot be undone.`
          : `确认删除 Redis Key「${keyName}」？此操作不可撤销。`,
      )
    ) return;
    setSaving(true);
    setError("");
    try {
      await backend.redisKeyDelete(cfg, keyName);
      onLog(`DEL "${keyName}"`, true);
      await onDeleted();
    } catch (e) {
      setError(String(e));
      onLog(`DEL "${keyName}"`, false, String(e));
    } finally {
      setSaving(false);
    }
  }

  if (loading && !detail) {
    return <div className="loading-hint">{tr("正在读取 Redis Key 详情…", "Loading Redis key details…")}</div>;
  }

  return (
    <div className="redis-inspector">
      <div className="redis-inspector-head">
        <div className="redis-key-title">
          <Key size={14} />
          <span className="mono">{keyName}</span>
          {detail && <span className="badge-info">{detail.keyType.toUpperCase()}</span>}
          {detail && (
            <span className="muted">
              {locale === "en" ? `Size: ${detail.size}` : `大小：${detail.size}`}
            </span>
          )}
        </div>
        <div className="redis-inspector-actions">
          <label
            className="redis-ttl-box"
            title={tr("剩余过期时间（秒），-1 表示永不过期", "Remaining TTL in seconds (-1 means never expires)")}
          >
            <Clock size={12} />
            TTL(s)
            <input
              type="number"
              className="edit-input mono"
              style={{ width: 86 }}
              value={ttlInput}
              disabled={readOnly || saving}
              onChange={(e) => setTtlInput(e.target.value)}
            />
          </label>
          <button className="btn xs" disabled={loading || saving} onClick={() => void load()}>
            <RefreshCw size={12} />
            {tr("刷新", "Refresh")}
          </button>
          {!readOnly && detail && ["string", "hash", "list", "set", "zset"].includes(detail.keyType) && (
            <button className="btn primary xs" disabled={saving} onClick={() => void handleSave()}>
              <Save size={12} />
              {saving ? tr("保存中…", "Saving…") : tr("保存", "Save")}
            </button>
          )}
          {!cfg.readOnly && (
            <button className="btn danger xs" disabled={saving} onClick={() => void handleDelete()}>
              <Trash2 size={12} />
              {tr("删除 Key", "Delete Key")}
            </button>
          )}
        </div>
      </div>

      {partial && (
        <p className="muted">
          {locale === "en"
            ? `This collection has ${detail?.size} items; only a subset is shown. Use Redis commands to edit the full collection.`
            : `当前集合共 ${detail?.size} 个成员，仅展示部分数据。编辑完整集合请使用 Redis 命令。`}
        </p>
      )}
      {error && (
        <p className="group-error" role="alert">
          {error}
        </p>
      )}

      {detail?.keyType === "string" && (
        <textarea
          className="sql-area mono"
          style={{ minHeight: 240 }}
          value={strVal}
          disabled={readOnly || saving}
          onChange={(e) => setStrVal(e.target.value)}
        />
      )}

      {detail?.keyType === "hash" && (
        <div className="redis-collection">
          {!readOnly && (
            <button
              className="btn xs"
              style={{ marginBottom: 8 }}
              onClick={() => setHashRows((prev) => [...prev, { field: "", value: "" }])}
            >
              <Plus size={12} />
              {tr("添加 Field", "Add Field")}
            </button>
          )}
          <div className="table-wrap">
            <table className="info-table">
              <thead>
                <tr>
                  <th>Field</th>
                  <th>Value</th>
                  {!readOnly && <th style={{ width: 44 }}>{tr("操作", "Action")}</th>}
                </tr>
              </thead>
              <tbody>
                {hashRows.map((row, idx) => (
                  <tr key={idx}>
                    <td>
                      <input
                        className="edit-input mono"
                        value={row.field}
                        disabled={readOnly}
                        onChange={(e) =>
                          setHashRows((prev) =>
                            prev.map((item, i) => (i === idx ? { ...item, field: e.target.value } : item)),
                          )
                        }
                      />
                    </td>
                    <td>
                      <input
                        className="edit-input mono"
                        value={row.value}
                        disabled={readOnly}
                        onChange={(e) =>
                          setHashRows((prev) =>
                            prev.map((item, i) => (i === idx ? { ...item, value: e.target.value } : item)),
                          )
                        }
                      />
                    </td>
                    {!readOnly && (
                      <td>
                        <button
                          className="icon-btn"
                          onClick={() => setHashRows((prev) => prev.filter((_, i) => i !== idx))}
                        >
                          <X size={13} />
                        </button>
                      </td>
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}

      {(detail?.keyType === "list" || detail?.keyType === "set") && (
        <div className="redis-collection">
          {!readOnly && (
            <button
              className="btn xs"
              style={{ marginBottom: 8 }}
              onClick={() => setListItems((prev) => [...prev, ""])}
            >
              <Plus size={12} />
              {tr("添加元素", "Add Item")}
            </button>
          )}
          <div className="table-wrap">
            <table className="info-table">
              <thead>
                <tr>
                  <th style={{ width: 64 }}>#</th>
                  <th>{tr("元素值", "Value")}</th>
                  {!readOnly && <th style={{ width: 44 }}>{tr("操作", "Action")}</th>}
                </tr>
              </thead>
              <tbody>
                {listItems.map((val, idx) => (
                  <tr key={idx}>
                    <td className="mono muted">{idx}</td>
                    <td>
                      <input
                        className="edit-input mono"
                        value={val}
                        disabled={readOnly}
                        onChange={(e) =>
                          setListItems((prev) =>
                            prev.map((item, i) => (i === idx ? e.target.value : item)),
                          )
                        }
                      />
                    </td>
                    {!readOnly && (
                      <td>
                        <button
                          className="icon-btn"
                          onClick={() => setListItems((prev) => prev.filter((_, i) => i !== idx))}
                        >
                          <X size={13} />
                        </button>
                      </td>
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}

      {detail?.keyType === "zset" && (
        <div className="redis-collection">
          {!readOnly && (
            <button
              className="btn xs"
              style={{ marginBottom: 8 }}
              onClick={() => setZsetRows((prev) => [...prev, { member: "", score: "0" }])}
            >
              <Plus size={12} />
              {tr("添加成员", "Add Member")}
            </button>
          )}
          <div className="table-wrap">
            <table className="info-table">
              <thead>
                <tr>
                  <th style={{ width: 120 }}>Score</th>
                  <th>Member</th>
                  {!readOnly && <th style={{ width: 44 }}>{tr("操作", "Action")}</th>}
                </tr>
              </thead>
              <tbody>
                {zsetRows.map((row, idx) => (
                  <tr key={idx}>
                    <td>
                      <input
                        type="number"
                        className="edit-input mono"
                        value={row.score}
                        disabled={readOnly}
                        onChange={(e) =>
                          setZsetRows((prev) =>
                            prev.map((item, i) => (i === idx ? { ...item, score: e.target.value } : item)),
                          )
                        }
                      />
                    </td>
                    <td>
                      <input
                        className="edit-input mono"
                        value={row.member}
                        disabled={readOnly}
                        onChange={(e) =>
                          setZsetRows((prev) =>
                            prev.map((item, i) => (i === idx ? { ...item, member: e.target.value } : item)),
                          )
                        }
                      />
                    </td>
                    {!readOnly && (
                      <td>
                        <button
                          className="icon-btn"
                          onClick={() => setZsetRows((prev) => prev.filter((_, i) => i !== idx))}
                        >
                          <X size={13} />
                        </button>
                      </td>
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}

      {detail && !["string", "hash", "list", "set", "zset"].includes(detail.keyType) && (
        <div className="empty-hint">
          <p>
            {locale === "en"
              ? `Key type is "${detail.keyType}". Use the Redis command editor above to view or modify it.`
              : `Key 类型为「${detail.keyType}」，请使用上方 Redis 命令区查看或操作。`}
          </p>
        </div>
      )}
    </div>
  );
}
