import { useCallback, useEffect, useState } from "react";
import { isCallError } from "mygo-runtime";
import { Hub } from "../mygo";

type Backup = Record<string, unknown> & { id?: string; namespace?: string; created_at?: string; payload_version?: number; checksum?: string };

function parseBackups(raw: string): Backup[] {
  const parsed: unknown = JSON.parse(raw);
  if (!parsed || typeof parsed !== "object" || !Array.isArray((parsed as { backups?: unknown }).backups)) return [];
  return (parsed as { backups: unknown[] }).backups.filter((item): item is Backup => typeof item === "object" && item !== null);
}

function pretty(raw: string): string {
  try {
    return JSON.stringify(JSON.parse(raw), null, 2);
  } catch {
    return raw;
  }
}

export default function BackupRestore({ ready }: { ready: boolean }) {
  const [backups, setBackups] = useState<Backup[]>([]);
  const [namespace, setNamespace] = useState("");
  const [note, setNote] = useState("");
  const [selectedID, setSelectedID] = useState("");
  const [mode, setMode] = useState("dry_run");
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);

  const refresh = useCallback(async () => {
    if (!ready) return;
    setLoading(true);
    setError("");
    try {
      const raw = await Hub.backups("");
      const list = parseBackups(raw);
      setBackups(list);
      setSelectedID((current) => current || String(list[0]?.id ?? ""));
    } catch (err) {
      setError(isCallError(err) ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [ready]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function create() {
    if (!namespace.trim()) {
      setError("请输入命名空间；全量快照可填写 *。");
      return;
    }
    setLoading(true);
    setError("");
    try {
      const raw = await Hub.createBackup(namespace.trim(), note.trim());
      setMessage(pretty(raw));
      setNote("");
      await refresh();
    } catch (err) {
      setError(isCallError(err) ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  async function restore() {
    if (!selectedID) {
      setError("请先选择备份快照。");
      return;
    }
    if (mode !== "dry_run" && !window.confirm(mode === "replace" ? "replace 只会提交人工审批，不会在桌面端立即执行。继续？" : "确认执行 merge 恢复？")) return;
    setLoading(true);
    setError("");
    try {
      const raw = await Hub.restoreBackup(selectedID, mode);
      setMessage(pretty(raw));
      if (mode === "dry_run") setMode("merge");
    } catch (err) {
      setError(isCallError(err) ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  if (!ready) return <p className="p-4 text-sm text-neutral-500">本地 MCP 会话未就绪，备份页仅支持 lite 档位。</p>;

  return (
    <section className="grid min-h-0 gap-4 overflow-auto rounded-2xl border border-black/10 bg-white/70 p-4 dark:border-white/10 dark:bg-neutral-900/60 lg:grid-cols-[minmax(16rem,0.9fr)_minmax(0,1.4fr)]">
      <div className="space-y-4">
        <div className="flex items-center justify-between"><h2 className="text-sm font-semibold">备份快照</h2><button className="text-xs text-blue-600" onClick={() => void refresh()} disabled={loading}>刷新</button></div>
        {error && <p className="whitespace-pre-wrap text-sm text-red-600 dark:text-red-400">{error}</p>}
        {backups.length === 0 && !error && <p className="text-sm text-neutral-500">暂无可见快照。权限或存储错误会直接显示，不会伪装为空列表。</p>}
        <div className="space-y-2">
          {backups.map((backup) => {
            const id = String(backup.id ?? "");
            return <button key={id} className={`block w-full rounded-lg border p-2 text-left text-xs ${selectedID === id ? "border-blue-500 bg-blue-500/10" : "border-black/10 dark:border-white/10"}`} onClick={() => setSelectedID(id)}><span className="block font-mono">{id}</span><span>{String(backup.namespace ?? "*")} · {String(backup.created_at ?? "未提供时间")}</span><span className="block text-neutral-500">v{String(backup.payload_version ?? "?")} · {String(backup.checksum ?? "无校验和")}</span></button>;
          })}
        </div>
      </div>
      <div className="space-y-4">
        <div className="rounded-xl border border-black/10 p-3 dark:border-white/10"><h3 className="mb-2 text-sm font-semibold">创建快照</h3><div className="grid gap-2 sm:grid-cols-2"><input className="rounded-lg border bg-white/70 p-2 text-sm dark:bg-neutral-950/50" placeholder="命名空间或 *" value={namespace} onChange={(event) => setNamespace(event.target.value)} /><input className="rounded-lg border bg-white/70 p-2 text-sm dark:bg-neutral-950/50" placeholder="备注（可选）" value={note} onChange={(event) => setNote(event.target.value)} /></div><button className="mt-2 rounded-lg bg-blue-600 px-3 py-2 text-sm text-white disabled:opacity-50" disabled={loading} onClick={() => void create()}>创建快照</button></div>
        <div className="rounded-xl border border-black/10 p-3 dark:border-white/10"><h3 className="mb-2 text-sm font-semibold">恢复</h3><p className="mb-2 text-xs text-neutral-500">先 dry-run 查看差异；merge 才会执行恢复，replace 只提交人工审批。</p><div className="flex gap-2"><select className="rounded-lg border bg-white/70 p-2 text-sm dark:bg-neutral-950/50" value={selectedID} onChange={(event) => setSelectedID(event.target.value)}><option value="">选择快照</option>{backups.map((backup) => <option key={String(backup.id)} value={String(backup.id)}>{String(backup.id)}</option>)}</select><select className="rounded-lg border bg-white/70 p-2 text-sm dark:bg-neutral-950/50" value={mode} onChange={(event) => setMode(event.target.value)}><option value="dry_run">dry-run</option><option value="merge">merge</option><option value="replace">replace（人工审批）</option></select></div><button className="mt-2 rounded-lg bg-amber-600 px-3 py-2 text-sm text-white disabled:opacity-50" disabled={loading || !selectedID} onClick={() => void restore()}>执行恢复流程</button></div>
        {message && <pre className="max-h-80 overflow-auto whitespace-pre-wrap rounded-lg bg-black/5 p-3 font-mono text-xs dark:bg-white/5">{message}</pre>}
      </div>
    </section>
  );
}
